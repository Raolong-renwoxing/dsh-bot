import { useState } from "react";
import { Menu, X } from "lucide-react";
import { ChatCanvas } from "@/components/chat/ChatCanvas";
import { FloatingComposer } from "@/components/chat/FloatingComposer";
import { TopFloatingPill } from "@/components/layout/TopFloatingPill";
import { CommandPalette } from "@/components/modals/CommandPalette";
import { SettingsWizardModal } from "@/components/modals/SettingsWizardModal";
import { BotSidebar } from "@/components/sidebar/BotSidebar";
import { ToastStack } from "@/components/ui/ToastStack";
import { RoutinesView } from "@/components/views/RoutinesView";
import { TodayView } from "@/components/views/TodayView";
import { ChaoBotProvider, useChaoBot } from "@/store/useChaoBotStore";

function ChaoBotShell() {
  const { activeView, toasts, dismissToast } = useChaoBot();
  const [quickDispatchTrigger, setQuickDispatchTrigger] = useState(false);
  const [mobileDrawerOpen, setMobileDrawerOpen] = useState(false);

  return (
    <div className="relative flex h-full w-full overflow-hidden">
      {/* Desktop Left Anthropomorphic Bot Sidebar */}
      <div className="hidden h-full md:flex">
        <BotSidebar onQuickDispatchOpen={() => setQuickDispatchTrigger(true)} />
      </div>

      {/* Narrow-viewport Drawer Toggle */}
      <button
        type="button"
        onClick={() => setMobileDrawerOpen(true)}
        aria-label="打开会话列表"
        className="glass-surface fixed top-3.5 left-4 z-40 flex h-[36px] w-[36px] items-center justify-center rounded-full text-[var(--on-surface)] md:hidden"
      >
        <Menu className="h-4 w-4" />
      </button>

      {mobileDrawerOpen && (
        <div
          className="fixed inset-0 z-50 flex bg-black/60 backdrop-blur-[4px] md:hidden"
          onClick={(e) => {
            if (e.target === e.currentTarget) setMobileDrawerOpen(false);
          }}
        >
          <div className="relative h-full">
            <BotSidebar
              onNavigate={() => setMobileDrawerOpen(false)}
              onQuickDispatchOpen={() => {
                setMobileDrawerOpen(false);
                setQuickDispatchTrigger(true);
              }}
            />
            <button
              type="button"
              onClick={() => setMobileDrawerOpen(false)}
              aria-label="关闭会话列表"
              className="absolute top-3 right-3 rounded-full bg-white/10 p-1.5 text-[var(--on-surface)]"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>
      )}

      {/* Main Content Workspace */}
      <main className="relative flex h-full min-w-0 flex-1 flex-col overflow-hidden">
        <TopFloatingPill />

        {activeView === "chat" && (
          <>
            <ChatCanvas />
            <FloatingComposer
              externalDispatchOpen={quickDispatchTrigger}
              onExternalDispatchHandled={() => setQuickDispatchTrigger(false)}
            />
          </>
        )}
        {activeView === "today" && <TodayView />}
        {activeView === "routines" && <RoutinesView />}
      </main>

      {/* Modals & Overlays */}
      <SettingsWizardModal />
      <CommandPalette onQuickDispatchOpen={() => setQuickDispatchTrigger(true)} />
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
