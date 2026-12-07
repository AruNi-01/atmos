"use client";

import { getProjectGitValidation } from "@/features/project/lib/project-git-validation";
import React, { useState, useEffect, useCallback } from "react";
import { useTranslations } from "next-intl";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogFooter,
  Button,
  Label,
  Input,
} from "@workspace/ui";
import { useProjectStore } from "@/features/project/store/use-project-store";
import { wsProjectApi } from "@/api/ws-api";
import { FileBrowser } from "@/features/files/components/FileBrowser";
import { useWebSocket } from "@/features/connection/hooks/use-websocket";
import { useAtmosComputerStore } from "@/features/connection/lib/atmos-computer-store";
import { pickLocalDirectory } from "@/shared/lib/desktop-directory-picker";

interface CreateProjectDialogProps {
  isOpen: boolean;
  onClose: () => void;
}

export const CreateProjectDialog: React.FC<CreateProjectDialogProps> = ({ isOpen, onClose }) => {
  const t = useTranslations("project.createProjectDialog");
  const addProject = useProjectStore((s) => s.addProject);
  const { isConnected, connectionState } = useWebSocket();
  const connectionMode = useAtmosComputerStore((s) => s.connectionMode);
  // OS picker first when talking to the local machine. Atmos FileBrowser is
  // the fallback (and the only option for relay / remote computers).
  const preferOsPicker = connectionMode === "local";

  const [path, setPath] = useState("");
  const [name, setName] = useState("");
  const [isValidating, setIsValidating] = useState(false);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [validationError, setValidationError] = useState<string | null>(null);
  const [validationInfo, setValidationInfo] = useState<{
    isGitRepo: boolean;
    hasNestedGitRepo: boolean;
    defaultBranch: string | null;
  } | null>(null);
  const [showFileBrowser, setShowFileBrowser] = useState(false);
  const [isPickingDirectory, setIsPickingDirectory] = useState(false);

  useEffect(() => {
    setValidationInfo(null);
    setValidationError(null);
    setIsValidating(Boolean(path && isConnected));
    if (!path || !isConnected) return;
    let current = true;
    const timeoutId = setTimeout(async () => {
      try {
        const result = await wsProjectApi.validatePath(path);
        if (!current) return;
        if (!result.is_valid) {
          setValidationError(result.error || t("validation.invalidPath"));
          return;
        }
        if (result.suggested_name) {
          const suggestedName = result.suggested_name;
          setName((previous) => previous || suggestedName);
        }
        const gitValidation = getProjectGitValidation(result);
        setValidationInfo({
          isGitRepo: gitValidation === "root",
          hasNestedGitRepo: gitValidation === "nested",
          defaultBranch: result.default_branch,
        });
        if (gitValidation === "empty" || gitValidation === "incomplete") {
          setValidationError(
            t(
              gitValidation === "incomplete"
                ? "validation.gitScanIncomplete"
                : "validation.warningNotGitRepo",
            ),
          );
        }
      } catch (error) {
        if (current)
          setValidationError(error instanceof Error ? error.message : t("validation.failed"));
      } finally {
        if (current) setIsValidating(false);
      }
    }, 500);
    return () => {
      current = false;
      clearTimeout(timeoutId);
    };
  }, [path, isConnected, t]);

  const handleFileBrowserSelect = (
    selectedPath: string,
    _isGitRepo: boolean,
    suggestedName: string | null,
  ) => {
    setPath(selectedPath);
    if (suggestedName) {
      setName(suggestedName);
    }

    setShowFileBrowser(false);
  };

  const handleBrowse = useCallback(async () => {
    if (preferOsPicker) {
      setIsPickingDirectory(true);
      try {
        const selected = await pickLocalDirectory({
          defaultPath: path || undefined,
          title: t("fileBrowser.title"),
        });
        if (selected.status === "picked") {
          setPath(selected.path);
          setValidationInfo(null);
          setValidationError(null);
          return;
        }
        if (selected.status === "cancelled") {
          return;
        }
      } finally {
        setIsPickingDirectory(false);
      }
    }
    setShowFileBrowser(true);
  }, [preferOsPicker, path, t]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name || !path) return;

    setIsSubmitting(true);
    try {
      await addProject({
        name,
        mainFilePath: path,
      });
      onClose();
      setPath("");
      setName("");
      setValidationError(null);
      setValidationInfo(null);
    } catch (e) {
      setValidationError(e instanceof Error ? e.message : t("submit.failed"));
    } finally {
      setIsSubmitting(false);
    }
  };

  const handleClose = () => {
    setPath("");
    setName("");
    setValidationError(null);
    setValidationInfo(null);
    onClose();
  };

  return (
    <>
      <Dialog open={isOpen} onOpenChange={handleClose}>
        <DialogContent className="sm:max-w-[500px]">
          <DialogHeader>
            <DialogTitle>{t("title")}</DialogTitle>
          </DialogHeader>

          {/* 连接状态提示 */}
          {connectionState !== "connected" && (
            <div className="mb-4 rounded-md border border-yellow-200 bg-yellow-50 p-3 text-sm dark:border-yellow-800 dark:bg-yellow-900/20">
              <span className="text-yellow-700 dark:text-yellow-300">
                {connectionState === "connecting" && t("connection.connecting")}
                {connectionState === "reconnecting" && t("connection.reconnecting")}
                {connectionState === "disconnected" && t("connection.disconnected")}
              </span>
            </div>
          )}

          <form onSubmit={handleSubmit} className="grid gap-4 py-4">
            <div className="grid gap-2">
              <Label htmlFor="path">{t("fields.path.label")}</Label>
              <div className="flex items-stretch gap-2">
                <Input
                  id="path"
                  value={path}
                  onChange={(e) => setPath(e.target.value)}
                  placeholder={t("fields.path.placeholder")}
                  className="min-w-0 flex-1 font-mono text-sm"
                />
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => void handleBrowse()}
                  disabled={preferOsPicker ? isPickingDirectory : !isConnected}
                  className="h-9 shrink-0 cursor-pointer sm:h-9"
                >
                  {t("fields.path.browse")}
                </Button>
              </div>

              {/* 验证状态 */}
              {isValidating && (
                <p className="flex items-center gap-1 text-xs text-muted-foreground">
                  <span className="animate-spin">⏳</span> {t("validation.validating")}
                </p>
              )}

              {/* 验证信息 */}
              {validationInfo && !validationError && (
                <div className="space-y-1 text-xs">
                  {validationInfo.isGitRepo || validationInfo.hasNestedGitRepo ? (
                    <p className="flex items-center gap-1 text-green-600 dark:text-green-400">
                      <span>✓</span>{" "}
                      {t(
                        validationInfo.isGitRepo
                          ? "validation.gitRepoDetected"
                          : "validation.nestedGitRepoDetected",
                      )}
                      {validationInfo.defaultBranch && (
                        <span className="text-muted-foreground">
                          {t("validation.branch", { branch: validationInfo.defaultBranch })}
                        </span>
                      )}
                    </p>
                  ) : (
                    <p className="flex items-center gap-1 text-yellow-600 dark:text-yellow-400">
                      <span>⚠</span> {t("validation.notGitRepo")}
                    </p>
                  )}
                </div>
              )}

              {/* 错误信息 */}
              {validationError && (
                <p className="flex items-center gap-1 text-xs text-destructive">
                  <span>✗</span> {validationError}
                </p>
              )}
            </div>

            <div className="grid gap-2">
              <Label htmlFor="name">{t("fields.name.label")}</Label>
              <Input
                id="name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder={t("fields.name.placeholder")}
              />
              <p className="text-xs text-muted-foreground">{t("fields.name.help")}</p>
            </div>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={handleClose}
                className="cursor-pointer"
              >
                {t("actions.cancel")}
              </Button>
              <Button
                type="submit"
                disabled={
                  isSubmitting || !name || !path || Boolean(validationError && !validationInfo)
                }
                className="cursor-pointer"
              >
                {isSubmitting ? t("actions.importing") : t("actions.import")}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      <FileBrowser
        open={showFileBrowser}
        onOpenChange={setShowFileBrowser}
        onSelect={handleFileBrowserSelect}
        title={t("fileBrowser.title")}
        selectLabel={t("fileBrowser.select")}
        dirsOnly={true}
      />
    </>
  );
};
