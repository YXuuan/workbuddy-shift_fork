import { useCallback, useEffect, useState } from "react";
import { FilePlus2, FolderPlus, Loader2, RefreshCw, Trash2 } from "lucide-react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { CardContent } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { DemoAction } from "@/components/demo-action";
import * as api from "@/lib/api";
import type { FileSwitchConfigView, FileSwitchPathConfig, FileSwitchStatus } from "@/lib/types";

import { SettingsFieldRow } from "./rows";

const DEFAULT_RETENTION = 30;

/**
 * 「切号与同步」里的一段：本机路径按账号移动隔离，可选切换时备份。
 *
 * 口径（用户确认）：
 * - 所有切号都执行；切走把原路径整体移入隔离区，切回再整体移回；
 * - 每行可开 backupOnSwitch：切走前先复制一份备份（回滚点），默认关；
 * - 每行 backupRetentionDays：备份保留天数，默认 30，0 = 永不删；切号时与手动按钮都会清理。
 */
export function FileSwitchContent() {
  const [status, setStatus] = useState<FileSwitchStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [picking, setPicking] = useState<"file" | "dir" | null>(null);

  const load = useCallback(async () => {
    try {
      const next = await api.getFileSwitchStatus();
      setStatus(next);
      setError(null);
    } catch (cause) {
      setError(api.asError(cause));
    }
  }, []);

  useEffect(() => {
    if (api.isDemoMode()) return;
    void load();
  }, [load]);

  async function save(patch: { enabled?: boolean; paths?: FileSwitchPathConfig[] }) {
    setBusy(true);
    try {
      await api.saveFileSwitchConfig(patch);
      await load();
      return true;
    } catch (cause) {
      toast.error("保存失败", { description: api.asError(cause) });
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function pick(kind: "file" | "dir") {
    setPicking(kind);
    try {
      const picked = kind === "dir"
        ? await api.openDirectoryDialog({ title: "选择要随账号切换的目录" })
        : await api.openFileDialog({ title: "选择要随账号切换的文件" });
      if (picked) setDraft(picked);
    } catch (cause) {
      toast.error("无法打开选择器，请直接粘贴绝对路径", { description: api.asError(cause) });
    } finally {
      setPicking(null);
    }
  }

  function newPath(path: string): FileSwitchPathConfig {
    return { path, enabled: true, backupOnSwitch: false, backupRetentionDays: DEFAULT_RETENTION };
  }

  async function add() {
    const path = draft.trim();
    if (!path) return;
    const paths = [...(status?.config.paths ?? [])];
    if (paths.some((item) => item.path === path)) {
      toast.info("该路径已在列表中");
      return;
    }
    paths.push(newPath(path));
    if (await save({ paths })) setDraft("");
  }

  async function remove(path: string) {
    await save({ paths: (status?.config.paths ?? []).filter((item) => item.path !== path) });
  }

  function patchPath(path: string, patch: Partial<FileSwitchPathConfig>) {
    return (status?.config.paths ?? []).map((entry) =>
      entry.path === path ? { ...entry, ...patch } : entry,
    );
  }

  async function moveNow() {
    setBusy(true);
    try {
      const result = await api.saveFileSwitchSnapshotNow();
      const moved = result.paths.filter((item) => item.status === "moved").length;
      const failed = result.paths.filter((item) => item.status === "failed" || item.status === "partial");
      if (failed.length > 0) {
        toast.error(`已移入 ${moved} 项，${failed.length} 项失败`, { description: failed[0]?.reason ?? undefined });
      } else {
        toast.success(`已把 ${moved} 项移入当前账号隔离区`);
      }
      await load();
    } catch (cause) {
      toast.error("移入隔离区失败", { description: api.asError(cause) });
    } finally {
      setBusy(false);
    }
  }

  async function cleanup() {
    setBusy(true);
    try {
      const result = await api.cleanupFileSwitchBackups();
      toast.success(`已清理 ${result.removed} 份过期备份`);
      await load();
    } catch (cause) {
      toast.error("清理失败", { description: api.asError(cause) });
    } finally {
      setBusy(false);
    }
  }

  const config: FileSwitchConfigView | undefined = status?.config;
  const last = status?.lastResult;
  const pathStatus = status?.paths ?? [];

  return (
    <CardContent className="space-y-0 p-0">
      <div className="border-b border-border/50 px-4 py-3 text-xs leading-5 text-muted-foreground sm:px-5">
        切号时把列出的本机文件或整个目录按账号隔离：切走把原路径整体移到隔离区，切回再移回。
        隔离区与备份区都保留从盘符开始的完整路径，方便你按原路径手工替换。目标账号还没有隔离数据时，
        原路径会保持空。每行可单独开启「切换时备份」，并设置备份保留天数。
      </div>

      <SettingsFieldRow
        className="border-b border-border/50"
        label="切号包含切换文件"
        description="总开关。关闭后所有切号都不碰这些路径；未重启客户端时，运行中的客户端可能把文件内容改回。"
        htmlFor="file-switch-enabled"
      >
        <Switch
          id="file-switch-enabled"
          checked={config?.enabled ?? false}
          disabled={busy || !status}
          onCheckedChange={(checked) => void save({ enabled: checked })}
          aria-label="切号包含切换文件"
        />
      </SettingsFieldRow>

      {error ? <div className="px-4 py-2 text-xs text-destructive sm:px-5">{error}</div> : null}

      <div className="mx-4 flex flex-col gap-2 border-b border-border/50 py-2.5 sm:mx-5">
        <div className="flex flex-wrap items-center gap-2">
          <DemoAction>
            <Button size="sm" variant="outline" disabled={busy || picking !== null || !api.isDesktop()}
              onClick={() => void pick("file")} title="选择本机文件">
              {picking === "file" ? <Loader2 className="size-3.5 animate-spin" /> : <FilePlus2 className="size-3.5" />}
              选文件
            </Button>
          </DemoAction>
          <DemoAction>
            <Button size="sm" variant="outline" disabled={busy || picking !== null || !api.isDesktop()}
              onClick={() => void pick("dir")} title="选择本机目录">
              {picking === "dir" ? <Loader2 className="size-3.5 animate-spin" /> : <FolderPlus className="size-3.5" />}
              选目录
            </Button>
          </DemoAction>
          <Input
            className="h-8 min-w-0 flex-1 text-xs"
            placeholder="或粘贴绝对路径，例如 C:\Users\YXuuan\.workbuddy\app"
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => { if (event.key === "Enter") void add(); }}
            aria-label="要随账号切换的文件或目录路径"
          />
          <DemoAction>
            <Button size="sm" disabled={busy || !draft.trim()} onClick={() => void add()}>添加</Button>
          </DemoAction>
          <DemoAction>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => void load()}>
              <RefreshCw className="size-3.5" />刷新
            </Button>
          </DemoAction>
        </div>

        {pathStatus.length === 0 ? (
          <p className="text-xs text-muted-foreground">还没有添加路径；列表为空时切号不会改动任何内容。</p>
        ) : (
          <ul className="flex flex-col gap-2">
            {pathStatus.map((item) => {
              const matched = config?.paths.find((entry) => entry.path === item.path);
              return (
                <li key={item.path} className="flex flex-col gap-1.5 rounded-lg border border-border/60 px-2.5 py-2 text-xs">
                  <div className="flex flex-wrap items-center gap-2">
                    <div className="min-w-0 flex-1">
                      <div className="break-all font-mono text-[11px]" title={item.layout}>{item.path}</div>
                      <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[10px] text-muted-foreground">
                        <Badge variant="secondary" className="text-[10px] font-normal">
                          {item.kind === "directory" ? "目录" : item.kind === "file" ? "文件" : "当前不存在"}
                        </Badge>
                        <span>{item.isolated.length} 个账号已隔离</span>
                        <span>· {item.backupCount} 份备份</span>
                      </div>
                    </div>
                    <Switch checked={item.enabled} disabled={busy}
                      onCheckedChange={(checked) => void save({ paths: patchPath(item.path, { enabled: checked }) })}
                      aria-label={`启用 ${item.path}`} />
                    <DemoAction>
                      <Button size="sm" variant="ghost" disabled={busy} onClick={() => void remove(item.path)}
                        aria-label={`删除 ${item.path}`}>
                        <Trash2 className="size-3.5" />
                      </Button>
                    </DemoAction>
                  </div>
                  <div className="flex flex-wrap items-center gap-3 pl-0.5 text-[11px]">
                    <label className="flex items-center gap-1.5">
                      <Switch checked={matched?.backupOnSwitch ?? false} disabled={busy}
                        onCheckedChange={(checked) => void save({ paths: patchPath(item.path, { backupOnSwitch: checked }) })}
                        aria-label={`切换时备份 ${item.path}`} />
                      切换时备份
                    </label>
                    <label className="flex items-center gap-1.5 text-muted-foreground">
                      保留天数
                      <Input type="number" min={0} className="h-7 w-20 text-xs"
                        value={matched?.backupRetentionDays ?? DEFAULT_RETENTION}
                        disabled={busy || !matched?.backupOnSwitch}
                        onChange={(event) => {
                          const raw = Number(event.target.value);
                          const days = Number.isFinite(raw) ? Math.max(0, Math.min(36500, Math.trunc(raw))) : DEFAULT_RETENTION;
                          void save({ paths: patchPath(item.path, { backupRetentionDays: days }) });
                        }}
                        aria-label={`备份保留天数 ${item.path}`} />
                      <span>（0 = 永不删除）</span>
                    </label>
                  </div>
                </li>
              );
            })}
          </ul>
        )}

        <div className="flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground">
          <DemoAction>
            <Button size="sm" variant="outline" disabled={busy || pathStatus.length === 0} onClick={() => void moveNow()}>
              立即移入当前账号隔离区
            </Button>
          </DemoAction>
          <DemoAction>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => void cleanup()}>清理过期备份</Button>
          </DemoAction>
          <span>首次启用先点一次「立即移入」；切到新账号时若其隔离区为空，原路径会保持空。</span>
        </div>

        {status ? (
          <div className="text-[10px] leading-4 text-muted-foreground/80">
            <div className="break-all">隔离根：<code className="font-mono">{status.isolationRoot}</code></div>
            <div className="break-all">备份根：<code className="font-mono">{status.backupRoot}</code></div>
          </div>
        ) : null}
      </div>

      <div className="px-4 py-3 text-[11px] leading-5 text-muted-foreground sm:px-5">
        <div className="mb-1 font-medium text-foreground">上次结果</div>
        {last ? (
          <>
            <div>
              {last.trigger === "auto" ? "切号时自动" : "手动"} · {last.status} ·{" "}
              {new Date(last.at).toLocaleString("zh-CN")}
              {last.counts?.backupsCleaned ? ` · 清理 ${last.counts.backupsCleaned} 份过期备份` : ""}
              {last.note ? <span className="ml-1 text-foreground/70">（{last.note}）</span> : null}
            </div>
            {last.paths.slice(0, 3).map((item, index) => (
              <div key={`${item.path}-${index}`} className="break-all">
                {item.path}：{item.status}{item.reason ? `（${item.reason}）` : ""}
              </div>
            ))}
          </>
        ) : (
          <div>还没有执行过路径切换。</div>
        )}
      </div>
    </CardContent>
  );
}
