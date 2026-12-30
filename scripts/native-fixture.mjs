import { execFileSync } from "node:child_process";
import { resolve } from "node:path";

export const exe = resolve(process.env.CHAOBOT_TEST_EXE || "target/ChaoBot.exe");

export function testWindows(dir, role = "--chat-window") {
  const script = String.raw`
    $ErrorActionPreference = "Stop"
    $profileArg = [regex]::Escape($env:TEST_CHAOBOT_DIR)
    $role = [regex]::Escape($env:TEST_CHAOBOT_ROLE)
    $pattern = '^(?:"[^"]+"|\S+)\s+' + $role + '\s+--data-dir\s+"?' + $profileArg + '"?(?:\s|$)'
    $windows = @(Get-CimInstance Win32_Process -Filter "Name = 'ChaoBot.exe'" |
      Where-Object { $_.ExecutablePath -eq $env:TEST_CHAOBOT_EXE -and $_.CommandLine -match $pattern } |
      ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } |
      Where-Object MainWindowHandle -ne ([IntPtr]::Zero) |
      Select-Object Id,MainWindowTitle,PrivateMemorySize64,WorkingSet64)
    ConvertTo-Json -InputObject $windows -Compress
  `;
  return JSON.parse(execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], {
    encoding: "utf8", timeout: 10000, windowsHide: true,
    env: { ...process.env, TEST_CHAOBOT_EXE: exe, TEST_CHAOBOT_DIR: dir, TEST_CHAOBOT_ROLE: role },
  }));
}
