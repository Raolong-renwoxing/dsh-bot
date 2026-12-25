import { cn } from "@/lib/utils";

export function ChatSkeleton() {
  return (
    <div className="mx-auto flex w-full max-w-[780px] flex-col gap-5 px-6 pt-24 pb-32">
      <div className="flex items-start gap-3">
        <div className="skeleton-shimmer h-8 w-8 rounded-[10px]" />
        <div className="flex flex-1 flex-col gap-2.5">
          <div className="skeleton-shimmer h-4 w-36 rounded-md" />
          <div className="skeleton-shimmer h-14 w-full max-w-[560px] rounded-[16px]" />
          <div className="skeleton-shimmer h-16 w-full max-w-[600px] rounded-[16px]" />
        </div>
      </div>
      <div className="flex justify-end">
        <div className="skeleton-shimmer h-11 w-64 rounded-[18px]" />
      </div>
      <div className="flex items-start gap-3">
        <div className="skeleton-shimmer h-8 w-8 rounded-[10px]" />
        <div className="flex flex-1 flex-col gap-2.5">
          <div className="skeleton-shimmer h-20 w-full max-w-[580px] rounded-[16px]" />
        </div>
      </div>
    </div>
  );
}

export function SkeletonLine({ className }: { className?: string }) {
  return <div className={cn("skeleton-shimmer rounded-md", className)} />;
}
