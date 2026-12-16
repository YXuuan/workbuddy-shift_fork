import { useCallback, useEffect, useState } from "react";
import { FilePlus2, Loader2, RefreshCw, Trash2 } from "lucide-react";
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

/**
 * 「切号与同步」里的一段：把本机整份文件按账号各存一份快照，切号时保存 / 还原。
 *
 * 口径（用户确认）：
 * - 所有切号都执行，未重启客户端时报告提示可能被运行中的客户端改回；
 * - 目标账号无快照时**先备份现场再删除该文件**，可在 `backups/file-switch/conflicts/` 找回；
 * - 被覆盖的旧快照留在 `history/`；每个文件独立处理，失败不阻断切号。
 */
export function FileSwitchContent() {
  const [status, setStatus] = useState<FileSwitchStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [picking, setPicking] = useState(false);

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

  async function pick() {
    setPicking(true);
    try {
      const picked = await api.openFileDialog({
        title: "选择要随账号切换的文件",
        filters: [{ name: "所有文件", extensions: ["*"] }],
      });
      if (picked) setDraft(picked);
    } catch (cause) {
      toast.error("无法打开文件选择器，请直接粘贴绝对路径", {
        description: api.asError(cause),
      });
    } finally {
      setPicking(false);
    }
  }

  async function add() {
    const path = draft.trim();
    if (!path) return;
    const paths = [...(status?.config.paths ?? [])];
    if (paths.some((item) => item.path === path)) {
      toast.info("该路径已在列表中");
      return;
    }
    paths.push({ path, enabled: true });
    if (await save({ paths })) setDraft("");
  }

  async function remove(path: string) {
    await save({
      paths: (status?.config.paths ?? []).filter((item) => item.path !== path),
    });
  }

  async function snapshotNow() {
    setBusy(true);
    try {
      const result = await api.saveFileSwitchSnapshotNow();
      const saved = result.paths.filter((item) => item.status === "synced").length;
      const failed = result.paths.filter(
        (item) => item.status === "failed" || item.status === "partial",
      );
      if (failed.length > 0) {
        toast.error(`已保存 ${saved} 个文件，${failed.length} 个失败`, {
          description: failed[0]?.reason ?? undefined,
        });
      } else {
        toast.success(`已保存 ${saved} 个文件到当前账号`);
      }
      await load();
    } catch (cause) {
      toast.error("保存快照失败", { description: api.asError(cause) });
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
        切号时把列出的本机文件按账号各存一份：切走先保存当前内容，切到目标账号时还原该账号的快照。
        目标账号还没有快照时，会<span className="text-foreground/80">先备份现场再删除该文件</span>
        （可在 <code className="font-mono">backups/file-switch/conflicts/</code> 找回）；被覆盖的旧快照留在 history/。
        快照是文件原始字节，可能包含敏感信息，只存本机。
      </div>

      <SettingsFieldRow
        className="border-b border-border/50"
        label="切号包含切换文件"
        description="总开关。关闭后所有切号都不碰这些文件；未重启客户端时，运行中的客户端可能把文件内容改回。"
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
            <Button
              size="sm"
              variant="outline"
              disabled={busy || picking || !api.isDesktop()}
              title={api.isDesktop() ? "选择本机文件" : "网页版请用下方输入框填写绝对路径"}
              onClick={() => void pick()}
            >
              {picking ? <Loader2 className="size-3.5 animate-spin" /> : <FilePlus2 className="size-3.5" />}
              选择文件
            </Button>
          </DemoAction>
          <Input
            className="h-8 min-w-0 flex-1 text-xs"
            placeholder="或粘贴绝对路径，例如 C:\\Users\\YXuuan\\.workbuddy\\app\\app-config.json"
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void add();
            }}
            aria-label="要随账号切换的文件路径"
          />
          <DemoAction>
            <Button size="sm" disabled={busy || !draft.trim()} onClick={() => void add()}>
              添加文件
            </Button>
          </DemoAction>
          <DemoAction>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => void load()}>
              <RefreshCw className="size-3.5" />
              刷新
            </Button>
          </DemoAction>
        </div>

        {pathStatus.length === 0 ? (
          <p className="text-xs text-muted-foreground">还没有添加文件；列表为空时切号不会改动任何文件。</p>
        ) : (
          <ul className="divide-y divide-border/40 rounded-lg border border-border/60">
            {pathStatus.map((item) => {
              const snapshots = item.snapshots.length;
              return (
                <li key={item.path} className="flex flex-wrap items-center gap-2 px-2.5 py-2 text-xs">
                  <div className="min-w-0 flex-1">
                    <div className="break-all font-mono text-[11px]" title={item.normalizedPath}>
                      {item.path}
                    </div>
                    <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[10px] text-muted-foreground">
                      {item.exists ? (
                        <Badge variant="secondary" className="text-[10px] font-normal">本机存在</Badge>
                      ) : (
                        <Badge variant="outline" className="text-[10px] font-normal">本机不存在</Badge>
                      )}
                      <span>{snapshots} 个账号已保存快照</span>
                      {snapshots > 0 ? <span>· 旧版留在 history/</span> : null}
                    </div>
                  </div>
                  <Switch
                    checked={item.enabled}
                    disabled={busy}
                    onCheckedChange={(checked) =>
                      void save({
                        paths: (status?.config.paths ?? []).map((entry) =>
                          entry.path === item.path ? { ...entry, enabled: checked } : entry,
                        ),
                      })
                    }
                    aria-label={`启用 ${item.path}`}
                  />
                  <DemoAction>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => void remove(item.path)}
                      aria-label={`删除 ${item.path}`}
                    >
                      <Trash2 className="size-3.5" />
                    </Button>
                  </DemoAction>
                </li>
              );
            })}
          </ul>
        )}

        <div className="flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground">
          <DemoAction>
            <Button size="sm" variant="outline" disabled={busy || pathStatus.length === 0} onClick={() => void snapshotNow()}>
              立即保存当前文件到当前账号
            </Button>
          </DemoAction>
          <span>首次启用时先点一次，为当前账号建立快照，避免切到别的账号时触发「无快照删除」。</span>
        </div>
      </div>

      <div className="px-4 py-3 text-[11px] leading-5 text-muted-foreground sm:px-5">
        <div className="mb-1 font-medium text-foreground">上次结果</div>
        {last ? (
          <>
            <div>
              {last.trigger === "auto" ? "切号时自动" : "手动"} · {last.status} ·{" "}
              {new Date(last.at).toLocaleString("zh-CN")}
              {last.note ? <span className="ml-1 text-foreground/70">（{last.note}）</span> : null}
            </div>
            {last.paths.slice(0, 3).map((item, index) => (
              <div key={`${item.path}-${index}`} className="break-all">
                {item.path}：{item.status}
                {item.reason ? `（${item.reason}）` : ""}
              </div>
            ))}
          </>
        ) : (
          <div>还没有执行过文件切换。</div>
        )}
      </div>
    </CardContent>
  );
}
