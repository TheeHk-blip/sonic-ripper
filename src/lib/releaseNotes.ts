const LAST_SEEN_VERSION_KEY = 'sonic-ripper.lastSeenVersion';
const PENDING_RELEASE_NOTES_KEY = 'sonic-ripper.pendingReleaseNotes';

export type PendingReleaseNotes = {
  version: string;
  notes: string;
};

function safeGet(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch (err) {
    console.error(`[releaseNotes] failed to read ${key}:`, err);
    return null;
  }
}

function safeSet(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch (err) {
    console.error(`[releaseNotes] failed to write ${key}:`, err);
  }
}

function safeRemove(key: string): void {
  try {
    localStorage.removeItem(key);
  } catch (err) {
    console.error(`[releaseNotes] failed to remove ${key}:`, err);
  }
}

/** Save the notes from the updater so they can be shown after relaunch. */
export function queueReleaseNotes(version: string, notes: string | null | undefined): void {
  const trimmed = notes?.trim();
  if (!trimmed) {
    safeRemove(PENDING_RELEASE_NOTES_KEY);
    return;
  }

  safeSet(PENDING_RELEASE_NOTES_KEY, JSON.stringify({ version, notes: trimmed }));
}

export type VersionCheckResult = {
  upgraded: boolean;
  notes: PendingReleaseNotes | null;
};

/**
 * Checks whether this launch is the first run of a new version and returns any
 * matching queued notes once. Fresh installs and same-version launches are skipped.
 */
export function consumeReleaseNotesCheck(currentVersion: string): VersionCheckResult {
  const lastSeenVersion = safeGet(LAST_SEEN_VERSION_KEY);
  safeSet(LAST_SEEN_VERSION_KEY, currentVersion);

  if (!lastSeenVersion || lastSeenVersion === currentVersion) {
    safeRemove(PENDING_RELEASE_NOTES_KEY);
    return { upgraded: false, notes: null };
  }

  const raw = safeGet(PENDING_RELEASE_NOTES_KEY);
  safeRemove(PENDING_RELEASE_NOTES_KEY);

  if (!raw) return { upgraded: true, notes: null };

  try {
    const pending = JSON.parse(raw) as Partial<PendingReleaseNotes>;
    if (
      pending.version !== currentVersion ||
      typeof pending.notes !== 'string' ||
      !pending.notes.trim()
    ) {
      return { upgraded: true, notes: null };
    }

    return { upgraded: true, notes: { version: currentVersion, notes: pending.notes.trim() } };
  } catch (err) {
    console.error('[releaseNotes] failed to parse saved notes:', err);
    return { upgraded: true, notes: null };
  }
}

/**
 * Returns the saved notes once, on the first launch of a new version.
 * Fresh installs and launches without a matching queued update are skipped.
 */
export function consumeReleaseNotesForVersion(currentVersion: string): PendingReleaseNotes | null {
  return consumeReleaseNotesCheck(currentVersion).notes;
}
