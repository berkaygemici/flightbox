import { writeFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { optionsScript } from '../lib/unityOptions';

const defaults = {
  environment: 'production', devEnvironment: true, release: '', windows: true, macos: true, linux: true, android: true, ios: true,
  appHangs: true, appHangSeconds: 5, sessions: true, screenshots: false, hierarchy: false, pii: false, il2cppLines: true,
};

describe('optionsScript', () => {
  it('writes a SentryOptionsConfiguration with Sentry Unity 4.8 option names', () => {
    const s = optionsScript(defaults);
    expect(s).toContain('public class FlightboxSentryOptions : SentryOptionsConfiguration');
    expect(s).toContain('public override void Configure(SentryUnityOptions options)');
    expect(s).toContain('options.Environment = Debug.isDebugBuild ? "development" : "production";');
    expect(s).toContain('options.EnableAppHangTracking = true;');
    expect(s).toContain('options.AppHangTimeout = TimeSpan.FromSeconds(5);');
    expect(s).toContain('options.SendDefaultPii = false;');
    expect(s).not.toContain('options.Release');
    // The Unity check compiles this file in a real project (see the commit message).
    if (process.env.FLIGHTBOX_EMIT_SCRIPT) writeFileSync(process.env.FLIGHTBOX_EMIT_SCRIPT, s);
  });

  it('quotes values as C# strings', () => {
    const s = optionsScript({ ...defaults, environment: 'demo "x"', devEnvironment: false, release: 'my-game@1.2.0', appHangs: false });
    expect(s).toContain('options.Environment = "demo \\"x\\"";');
    expect(s).toContain('options.Release = "my-game@1.2.0";');
    expect(s).toContain('options.EnableAppHangTracking = false;');
    expect(s).not.toContain('AppHangTimeout');
  });
});
