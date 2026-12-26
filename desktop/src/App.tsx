import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { X } from "lucide-react";
import { ChatCanvas } from "@/components/chat/ChatCanvas";
import { FloatingComposer } from "@/components/chat/FloatingComposer";
import { TopFloatingPill } from "@/components/layout/TopFloatingPill";
import { CommandPalette } from "@/components/modals/CommandPalette";
import { SettingsWizardModal } from "@/components/modals/SettingsWizardModal";
import { BotSidebar } from "@/components/sidebar/BotSidebar";
import { ToastStack } from "@/components/ui/ToastStack";
import { RoutinesView } from "@/components/views/RoutinesView";
import { TodayView } from "@/components/views/TodayView";
import { isTauriDesktop } from "@/services/platform";
import { ChaoBotProvider, useChaoBot } from "@/store/useChaoBotStore";

function ChaoBotShell() {
  const { activeView, toasts, dismissToast } = useChaoBot();
  const [mobileDrawerOpen, setMobileDrawerOpen] = useState(false);

  useEffect(() => {
    if (!isTauriDesktop()) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    const win = getCurrentWindow();

    const syncMaximized = async () => {
      try {
        const maximized = await win.isMaximized();
        if (active) {
          document.documentElement.dataset.windowMaximized = maximized ? "true" : "false";
        }
      } catch {
        // Ignore window query errors outside desktop runtime
      }
    };

    void syncMaximized();
    void win
      .onResized(() => {
        void syncMaximized();
      })
      .then((fn) => {
        if (active) {
          unlisten = fn;
        } else {
          fn();
        }
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  return (
    <div className="app-window-shell relative flex h-full w-full overflow-hidden">
      <div className="hidden h-full md:flex">
        <BotSidebar />
      </div>

      {mobileDrawerOpen && (
        <div
          className="fixed inset-0 z-50 flex bg-black/60 backdrop-blur-[4px] md:hidden"
          onClick={(e) => {
            if (e.target === e.currentTarget) setMobileDrawerOpen(false);
          }}
        >
          <div className="relative h-full max-w-[84dvw]">
            <BotSidebar onNavigate={() => setMobileDrawerOpen(false)} />
            <button
              type="button"
              onClick={() => setMobileDrawerOpen(false)}
              aria-label="关闭会话列表"
              className="absolute top-3 right-3 flex min-h-8 min-w-8 items-center justify-center rounded-[var(--r-sm)] bg-white/10 p-1.5 text-[var(--on-surface)]"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>
      )}

      <main className="chaobot-main relative flex h-full min-w-0 flex-1 flex-col overflow-hidden">
        <TopFloatingPill onOpenMobileDrawer={() => setMobileDrawerOpen(true)} />

        {activeView === "chat" && (
          <>
            <ChatCanvas />
            <FloatingComposer />
          </>
        )}
        {activeView === "today" && <TodayView />}
        {activeView === "routines" && <RoutinesView />}
      </main>

      <SettingsWizardModal />
      <CommandPalette />
      <ToastStack toasts={toasts} onDismiss={dismissToast} />
    </div>
  );
}

export default function App() {
  return (
    <ChaoBotProvider>
      <ChaoBotShell />
    </ChaoBotProvider>
  );
}
