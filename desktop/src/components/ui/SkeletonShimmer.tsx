import { cn } from "@/lib/utils";

export function ChatSkeleton() {
  return (
    <div className="mx-auto flex w-full max-w-[min(50rem,100%)] flex-col gap-5 px-[var(--canvas-px)] pt-[var(--master-top-offset)] pb-28">
      <div className="flex items-start gap-3">
        <div className="skeleton-shimmer h-8 w-8 rounded-[var(--r-sm)]" />
        <div className="flex flex-1 flex-col gap-2.5">
          <div className="skeleton-shimmer h-4 w-36 rounded-[var(--r-xs)]" />
          <div className="skeleton-shimmer h-14 w-full max-w-[35rem] rounded-[var(--r-card)]" />
          <div className="skeleton-shimmer h-16 w-full max-w-[37.5rem] rounded-[var(--r-card)]" />
        </div>
      </div>
      <div className="flex justify-end">
        <div className="skeleton-shimmer h-11 w-64 max-w-[80%] rounded-[var(--r-card)]" />
      </div>
      <div className="flex items-start gap-3">
        <div className="skeleton-shimmer h-8 w-8 rounded-[var(--r-sm)]" />
        <div className="flex flex-1 flex-col gap-2.5">
          <div className="skeleton-shimmer h-20 w-full max-w-[36rem] rounded-[var(--r-card)]" />
        </div>
      </div>
    </div>
  );
}

export function SkeletonLine({ className }: { className?: string }) {
  return <div className={cn("skeleton-shimmer rounded-md", className)} />;
}
