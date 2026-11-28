// Steam's game downloads compete with the update for network and disk, so they
// are paused while it runs and switched back on when it ends.

const FLAG = 'steam-maintenance:downloads-paused';
/** An idle report this soon after pausing was taken before the worker came up. */
const SETTLE_MS = 5000;

interface Downloads {
  EnableAllDownloads(enable: boolean): void;
  RegisterForDownloadOverview(callback: (overview: { paused: boolean }) => void): { unregister(): void };
}

const downloads = (): Downloads | undefined => (window as any).SteamClient?.Downloads;

let userPaused = false;
let pausedAt = 0;

/** Track whether the user has paused downloads themselves, so that pause is left alone. */
export function watchDownloads(): () => void {
  try {
    const registration = downloads()?.RegisterForDownloadOverview((overview) => {
      userPaused = overview.paused && !localStorage.getItem(FLAG);
    });
    return () => registration?.unregister();
  } catch (err) {
    console.error('[System Update] downloads:', err);
    return () => undefined;
  }
}

/** Call once the worker is running. */
export function pauseDownloads() {
  if (userPaused) return;
  try {
    // Outlives a reboot, in case Steam comes back still paused.
    localStorage.setItem(FLAG, '1');
    pausedAt = Date.now();
    downloads()?.EnableAllDownloads(false);
  } catch (err) {
    console.error('[System Update] pausing downloads:', err);
  }
}

/** Call whenever the worker is known to be idle; undoes only our own pause. */
export function resumeDownloads() {
  try {
    if (!localStorage.getItem(FLAG) || Date.now() - pausedAt < SETTLE_MS) return;
    localStorage.removeItem(FLAG);
    downloads()?.EnableAllDownloads(true);
  } catch (err) {
    console.error('[System Update] resuming downloads:', err);
  }
}
