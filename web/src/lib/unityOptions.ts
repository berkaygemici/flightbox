// The Sentry Unity options script the setup guide generates. Option names and defaults follow
// Sentry Unity 4.8 (src/Sentry.Unity/SentryUnityOptions.cs and SentryOptionsConfiguration.cs).

export interface Choices {
  environment: string;
  devEnvironment: boolean;
  release: string;
  windows: boolean;
  macos: boolean;
  linux: boolean;
  android: boolean;
  ios: boolean;
  appHangs: boolean;
  appHangSeconds: number;
  sessions: boolean;
  screenshots: boolean;
  hierarchy: boolean;
  pii: boolean;
  il2cppLines: boolean;
}

export const DEFAULTS: Choices = {
  environment: 'production',
  devEnvironment: true,
  release: '',
  windows: true,
  macos: true,
  linux: true,
  android: true,
  ios: true,
  appHangs: true,
  appHangSeconds: 5,
  sessions: true,
  screenshots: false,
  hierarchy: false,
  pii: false,
  il2cppLines: true,
};

/** The options script for Tools → Sentry → Options Config (SentryOptionsConfiguration template). */
export function optionsScript(c: Choices): string {
  const lines: string[] = [];
  const env = JSON.stringify(c.environment || 'production');
  lines.push(c.devEnvironment ? `options.Environment = Debug.isDebugBuild ? "development" : ${env};` : `options.Environment = ${env};`);
  if (c.release.trim()) lines.push(`options.Release = ${JSON.stringify(c.release.trim())};`);
  lines.push('');
  lines.push('// Native crashes (minidumps) per platform');
  lines.push(`options.WindowsNativeSupportEnabled = ${c.windows};`);
  lines.push(`options.MacosNativeSupportEnabled = ${c.macos};`);
  lines.push(`options.LinuxNativeSupportEnabled = ${c.linux};`);
  lines.push(`options.AndroidNativeSupportEnabled = ${c.android};`);
  lines.push(`options.IosNativeSupportEnabled = ${c.ios};`);
  lines.push(`options.Il2CppLineNumberSupportEnabled = ${c.il2cppLines};`);
  lines.push('');
  lines.push('// Freezes and release health');
  // EnableAppHangTracking/AppHangTimeout replace the deprecated C# ANR watchdog in Sentry Unity 4.x.
  lines.push(`options.EnableAppHangTracking = ${c.appHangs};`);
  if (c.appHangs) lines.push(`options.AppHangTimeout = TimeSpan.FromSeconds(${Math.max(1, Math.round(c.appHangSeconds))});`);
  lines.push(`options.AutoSessionTracking = ${c.sessions};`);
  lines.push('');
  lines.push('// What an event carries');
  lines.push(`options.AttachScreenshot = ${c.screenshots};`);
  lines.push(`options.AttachViewHierarchy = ${c.hierarchy};`);
  lines.push(`options.SendDefaultPii = ${c.pii};`);
  const body = lines.map((l) => (l ? `        ${l}` : '')).join('\n');
  return `using System;
using Sentry.Unity;
using UnityEngine;

public class FlightboxSentryOptions : SentryOptionsConfiguration
{
    public override void Configure(SentryUnityOptions options)
    {
${body}
    }
}`;
}

