import { useCallback, useEffect, useRef, useState } from 'react';
import { getVersion } from '@tauri-apps/api/app';
import { invoke } from '@tauri-apps/api/core';
import { consumeReleaseNotesCheck, type PendingReleaseNotes } from '../lib/releaseNotes';

export function useReleaseNotesCheck() {
  const [releaseNotes, setReleaseNotes] = useState<PendingReleaseNotes | null>(null);
  const checkedRef = useRef(false);

  useEffect(() => {
    if (checkedRef.current) return;
    checkedRef.current = true;
    let active = true;

    getVersion()
      .then(async version => {
        const result = consumeReleaseNotesCheck(version);
        if (result.notes) {
          if (active) setReleaseNotes(result.notes);
          return;
        }
        if (!result.upgraded) return;

        // Fall back to the GitHub release body if latest.json had empty notes
        // or the user updated outside the in-app updater.
        const fetched = await invoke<string | null>('fetch_release_notes', { version });
        const trimmed = fetched?.trim();
        if (active && trimmed) {
          setReleaseNotes({ version, notes: trimmed });
        }
      })
      .catch(err => console.error('[ReleaseNotes] failed to read release notes:', err));

    return () => {
      active = false;
    };
  }, []);

  const dismissReleaseNotes = useCallback(() => setReleaseNotes(null), []);

  return { releaseNotes, dismissReleaseNotes };
}
