import { useState } from "react";
import { CalendarClock, CheckCircle2, Loader2, Play, Plus, X } from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { StatusDot } from "@/components/ui/StatusDot";
import { Switch } from "@/components/ui/Switch";
import { cn, formatRelativeTime, WORKER_META } from "@/lib/utils";
import { useChaoBot } from "@/store/useChaoBotStore";
import type { WorkerKind } from "@/types/chaobot";

export function RoutinesView() {
  const { routines, config, toggleRoutine, runRoutineNow, createRoutine } = useChaoBot();

  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [cron, setCron] = useState("0 9 * * 1-5");
  const [cronLabel, setCronLabel] = useState("工作日 09:00");
  const [worker, setWorker] = useState<WorkerKind>("claude");
  const [repoRoot, setRepoRoot] = useState(config.tools.defaultRepoRoot);

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    createRoutine({
      name: name.trim(),
      description: description.trim() || "按计划自动检查仓库与运行状态并推送摘要。",
      cron: cron.trim() || "0 9 * * 1-5",
      cronLabel: cronLabel.trim() || cron.trim(),
      worker,
      repoRoot: repoRoot.trim() || config.tools.defaultRepoRoot,
    });
    setName("");
    setDescription("");
    setAdding(false);
  };

  return (
    <div className="animate-session-enter h-full flex-1 overflow-y-auto px-5 pt-[82px] pb-16">
      <div className="mx-auto flex w-full max-w-[820px] flex-col gap-5">
        <div className="flex flex-wrap items-end justify-between gap-3">
          <div>
            <h1 className="text-[22px] font-medium tracking-[-0.015em] text-[#f4f4f6]">例行维护</h1>
            <p className="mt-1 text-[13.5px] text-[#f4f4f6]/56">
              让 Worker 按计划执行仓库巡检、日志分析与环境自检；涉及破坏性清理仍会先弹窗审批。
            </p>
          </div>
          <button
            id="add-routine-btn"
            type="button"
            onClick={() => setAdding((v) => !v)}
            className="inline-flex items-center gap-1.5 rounded-full bg-[#f4f4f6] px-4 py-2 text-[13px] font-medium text-[#0e0e10] transition-transform hover:scale-[1.01] active:scale-[0.99]"
          >
            {adding ? <X className="h-3.5 w-3.5" /> : <Plus className="h-3.5 w-3.5" />}
            {adding ? "收起表单" : "新建例行任务"}
          </button>
        </div>

        {/* Inline New Routine Composer */}
        {adding && (
          <form
            onSubmit={handleCreate}
            className="glass-modal animate-modal-enter flex flex-col gap-3.5 rounded-[22px] p-5"
          >
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <label className="flex flex-col gap-1.5 text-[12.5px] text-[#f4f4f6]/70">
                任务名称
                <input
                  required
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="例如：每日构建产物与缓存体检"
                  className="rounded-[12px] border border-white/[0.1] bg-[#0e0e10]/70 px-3 py-2 text-[13.5px] text-[#f4f4f6] placeholder:text-[#f4f4f6]/36 focus:border-[#7cc4ff]/60 focus:outline-none"
                />
              </label>
              <label className="flex flex-col gap-1.5 text-[12.5px] text-[#f4f4f6]/70">
                执行时间说明
                <input
                  value={cronLabel}
                  onChange={(e) => setCronLabel(e.target.value)}
                  placeholder="工作日 09:00"
                  className="rounded-[12px] border border-white/[0.1] bg-[#0e0e10]/70 px-3 py-2 text-[13.5px] text-[#f4f4f6] placeholder:text-[#f4f4f6]/36 focus:border-[#7cc4ff]/60 focus:outline-none"
                />
              </label>
            </div>

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              <label className="flex flex-col gap-1.5 text-[12.5px] text-[#f4f4f6]/70">
                Cron 表达式
                <input
                  value={cron}
                  onChange={(e) => setCron(e.target.value)}
                  className="rounded-[12px] border border-white/[0.1] bg-[#0e0e10]/70 px-3 py-2 font-mono text-[13px] text-[#f4f4f6] focus:border-[#7cc4ff]/60 focus:outline-none"
                />
              </label>
              <label className="flex flex-col gap-1.5 text-[12.5px] text-[#f4f4f6]/70">
                指派 Worker
                <select
                  value={worker}
                  onChange={(e) => setWorker(e.target.value as WorkerKind)}
                  className="rounded-[12px] border border-white/[0.1] bg-[#141418] px-3 py-2 text-[13.5px] text-[#f4f4f6] focus:border-[#7cc4ff]/60 focus:outline-none"
                >
                  <option value="claude">Claude Code</option>
                  <option value="codex">Codex</option>
                  <option value="dsh">DSH</option>
                </select>
              </label>
              <label className="flex flex-col gap-1.5 text-[12.5px] text-[#f4f4f6]/70">
                目标仓库路径
                <input
                  value={repoRoot}
                  onChange={(e) => setRepoRoot(e.target.value)}
                  className="rounded-[12px] border border-white/[0.1] bg-[#0e0e10]/70 px-3 py-2 font-mono text-[12.5px] text-[#f4f4f6] focus:border-[#7cc4ff]/60 focus:outline-none"
                />
              </label>
            </div>

            <label className="flex flex-col gap-1.5 text-[12.5px] text-[#f4f4f6]/70">
              例行检查指令
              <input
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder="描述检查内容与汇报要求…"
                className="rounded-[12px] border border-white/[0.1] bg-[#0e0e10]/70 px-3 py-2 text-[13.5px] text-[#f4f4f6] placeholder:text-[#f4f4f6]/36 focus:border-[#7cc4ff]/60 focus:outline-none"
              />
            </label>

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setAdding(false)}
                className="rounded-full border border-white/[0.12] px-4 py-1.5 text-[13px] text-[#f4f4f6]/75 hover:bg-white/[0.06]"
              >
                取消
              </button>
              <button
                type="submit"
                className="rounded-full bg-[#7cc4ff] px-4 py-1.5 text-[13px] font-semibold text-[#0b121a] hover:bg-[#9ad2ff]"
              >
                保存并启用
              </button>
            </div>
          </form>
        )}

        {/* Routine Cards */}
        <div className="flex flex-col gap-3">
          {routines.map((item) => {
            const workerMeta = WORKER_META[item.worker];
            return (
              <article
                key={item.id}
                className={cn(
                  "glass-card rounded-[20px] p-4 transition-opacity",
                  !item.enabled && "opacity-65"
                )}
              >
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="flex min-w-0 items-start gap-3">
                    <BotAvatar kind={item.worker} size="sm" className="mt-0.5" />
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <h3 className="text-[15px] font-medium text-[#f4f4f6]">{item.name}</h3>
                        <span
                          className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                          style={{ color: workerMeta.color, backgroundColor: workerMeta.bg }}
                        >
                          {workerMeta.name}
                        </span>
                        <span className="inline-flex items-center gap-1 rounded-full bg-white/[0.06] px-2 py-0.5 font-mono text-[11px] text-[#f4f4f6]/62">
                          <CalendarClock className="h-3 w-3" />
                          {item.cronLabel}
                        </span>
                      </div>
                      <p className="mt-1 text-[13.5px] leading-relaxed text-[#f4f4f6]/62">
                        {item.description}
                      </p>
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-2.5">
                    <button
                      type="button"
                      disabled={item.running}
                      onClick={() => void runRoutineNow(item.id)}
                      className="inline-flex h-8 items-center gap-1.5 rounded-full border border-white/[0.1] bg-white/[0.05] px-3 text-[12.5px] font-medium text-[#f4f4f6]/86 transition-colors hover:bg-white/[0.11] disabled:opacity-50"
                    >
                      {item.running ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin text-[#34d399]" />
                      ) : (
                        <Play className="h-3 w-3 fill-current" />
                      )}
                      {item.running ? "执行中…" : "立即执行"}
                    </button>
                    <Switch
                      checked={item.enabled}
                      onCheckedChange={(v) => toggleRoutine(item.id, v)}
                      ariaLabel={`启用或暂停 ${item.name}`}
                    />
                  </div>
                </div>

                <div className="mt-3 flex flex-wrap items-center justify-between gap-2 border-t border-white/[0.06] pt-2.5 text-[12px] text-[#f4f4f6]/52">
                  <div className="flex min-w-0 items-center gap-2">
                    <StatusDot
                      variant={
                        item.running
                          ? "running"
                          : item.lastStatus === "warning"
                          ? "warning"
                          : item.lastStatus === "success"
                          ? "online"
                          : "muted"
                      }
                    />
                    <span className="truncate">{item.lastSummary}</span>
                  </div>
                  <div className="tnum flex shrink-0 items-center gap-3 font-mono text-[11.5px] text-[#f4f4f6]/44">
                    <span>{item.cron}</span>
                    {item.lastRunAt && (
                      <span className="inline-flex items-center gap-1">
                        <CheckCircle2 className="h-3 w-3 text-[#34d399]/75" />
                        上次 {formatRelativeTime(item.lastRunAt)}
                      </span>
                    )}
                  </div>
                </div>
              </article>
            );
          })}
        </div>
      </div>
    </div>
  );
}
